use std::collections::BTreeMap;

use serde_json::Value;

use super::MAX_FILE_BYTES;
use crate::proto::valid_model;

/// The shape a setting's value must have.
#[derive(Clone, Copy)]
enum Rule {
    Model,
    Bool,
    OneOf(&'static [&'static str]),
    /// Letters, digits, space, `_`, `.`, `-`; at most 64.
    Style,
    /// At most 64 bytes without control characters.
    ShortText,
    /// A whole number from 0 to this.
    UpTo(u64),
    /// At most 8 plain file names.
    FileNames,
}

impl Rule {
    /// The value as the server would write it, or `None` to drop it.
    fn apply(self, value: &Value) -> Option<Value> {
        let text_if = |ok: &dyn Fn(&str) -> bool| value.as_str().is_some_and(ok);
        let keep = match self {
            Self::Model => text_if(&|s| valid_model(s).is_ok()),
            Self::Bool => value.is_boolean(),
            Self::OneOf(words) => text_if(&|s| words.contains(&s)),
            Self::Style => text_if(&|s| is_name(s, b" _.-")),
            Self::ShortText => {
                text_if(&|s| (1..=64).contains(&s.len()) && !s.contains(char::is_control))
            }
            Self::UpTo(max) => return whole_number(value).filter(|n| *n <= max).map(Value::from),
            Self::FileNames => value.as_array().is_some_and(|list| {
                let name = |v: &Value| v.as_str().is_some_and(|s| is_name(s, b"._-"));
                list.len() <= 8 && list.iter().all(name)
            }),
        };
        keep.then(|| value.clone())
    }
}

fn is_name(s: &str, extra: &[u8]) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

/// TOML gives integers, JSON from the wire gives floats.
fn whole_number(value: &Value) -> Option<u64> {
    let number = value.as_number()?;
    number.as_u64().or_else(|| {
        let f = number.as_f64()?;
        // Up to 2^53 every whole float is exact.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        ((0.0..=9_007_199_254_740_992.0).contains(&f) && f.fract() == 0.0).then_some(f as u64)
    })
}

/// Per agent, the project settings that only change how the model behaves.
/// Whatever runs commands, sets environment or changes permissions is absent.
fn rules(agent: &str) -> &'static [(&'static str, Rule)] {
    match agent {
        "claude" => &[
            ("model", Rule::Model),
            (
                "effortLevel",
                Rule::OneOf(&["low", "medium", "high", "xhigh", "max"]),
            ),
            ("alwaysThinkingEnabled", Rule::Bool),
            ("outputStyle", Rule::Style),
            ("language", Rule::ShortText),
        ],
        "codex" => &[
            ("model", Rule::Model),
            (
                "model_reasoning_effort",
                Rule::OneOf(&[
                    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
                ]),
            ),
            ("model_verbosity", Rule::OneOf(&["low", "medium", "high"])),
            ("web_search", Rule::OneOf(&["disabled", "cached", "live"])),
            ("project_doc_max_bytes", Rule::UpTo(MAX_FILE_BYTES as u64)),
            ("project_doc_fallback_filenames", Rule::FileNames),
        ],
        _ => &[],
    }
}

/// The settings worth collecting for `agent`.
pub fn safe_setting_keys(agent: &str) -> impl Iterator<Item = &'static str> {
    rules(agent).iter().map(|(key, _)| *key)
}

/// Keeps only the allowed settings whose values have the expected shape.
pub fn filter_safe_settings(
    agent: &str,
    settings: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    rules(agent)
        .iter()
        .filter_map(|(key, rule)| {
            let value = rule.apply(settings.get(*key)?)?;
            Some(((*key).to_owned(), value))
        })
        .collect()
}
