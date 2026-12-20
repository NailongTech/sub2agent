//! Writing JSON byte for byte as Go's `json.Marshal`.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::Formatter;

use super::JsonError;

pub(super) fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, JsonError> {
    let mut out = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, GoFormat);
    value
        .serialize(&mut serializer)
        .map_err(|e| JsonError::new(e.to_string()))?;
    String::from_utf8(out).map_err(|_| JsonError::new("output is not UTF-8"))
}

/// The characters Go escapes beyond what JSON asks for.
fn extra_escape(c: char) -> Option<&'static str> {
    match c {
        '<' => Some("\\u003c"),
        '>' => Some("\\u003e"),
        '&' => Some("\\u0026"),
        '\u{2028}' => Some("\\u2028"),
        '\u{2029}' => Some("\\u2029"),
        _ => None,
    }
}

struct GoFormat;

impl Formatter for GoFormat {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        out: &mut W,
        text: &str,
    ) -> io::Result<()> {
        let mut from = 0;
        for (at, c) in text.char_indices() {
            if let Some(escape) = extra_escape(c) {
                out.write_all(text.get(from..at).unwrap_or_default().as_bytes())?;
                out.write_all(escape.as_bytes())?;
                from = at + c.len_utf8();
            }
        }
        out.write_all(text.get(from..).unwrap_or_default().as_bytes())
    }

    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, value: f64) -> io::Result<()> {
        let size = value.abs();
        if size != 0.0 && !(1e-6..1e21).contains(&size) {
            let text = format!("{value:e}");
            let signed = if text.contains("e-") {
                text
            } else {
                text.replace('e', "e+")
            };
            out.write_all(signed.as_bytes())
        } else {
            write!(out, "{value}")
        }
    }
}

/// Drops the space between tokens of checked JSON and escapes as Go does.
pub(super) fn compact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in text.chars() {
        if !in_string && matches!(c, ' ' | '\t' | '\n' | '\r') {
            continue;
        }
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            in_string = !in_string;
        }
        match extra_escape(c) {
            Some(escape) => out.push_str(escape),
            None => out.push(c),
        }
    }
    out
}
