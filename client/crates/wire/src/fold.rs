//! Key lookup the way both Go decoders (JSON and TOML) do it.

/// Whether `key` names the field `name` (ASCII) under Unicode simple case
/// folding. Beyond ASCII case only two letters fold onto ASCII ones: the long
/// s (U+017F) and the Kelvin sign (U+212A).
pub(crate) fn same_key(name: &str, key: &str) -> bool {
    let fold = |c: char| match c {
        '\u{17f}' => 's',
        '\u{212a}' => 'k',
        c => c.to_ascii_lowercase(),
    };
    name.chars().map(fold).eq(key.chars().map(fold))
}
