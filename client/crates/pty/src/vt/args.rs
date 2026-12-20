//! The parameters of a control sequence.

/// "1;2:3;;4" as 1, 2:3, (nothing), 4.
pub struct Args<'a>(Vec<&'a str>);

impl<'a> Args<'a> {
    pub fn new(text: &'a str) -> Self {
        Self(if text.is_empty() {
            Vec::new()
        } else {
            text.split(';').collect()
        })
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn text(&self, i: usize) -> &'a str {
        self.0.get(i).copied().unwrap_or_default()
    }

    pub fn part(&self, i: usize, part: usize) -> Option<&'a str> {
        self.text(i).split(':').nth(part)
    }

    /// The number at `i`, or `default` when it is missing or no number. Zero
    /// also means the default, as terminals do it.
    pub fn number(&self, i: usize, default: usize) -> usize {
        match self.part(i, 0).unwrap_or_default().parse::<i64>() {
            Ok(0) | Err(_) => default,
            Ok(n) => usize::try_from(n).unwrap_or(default).min(1 << 16),
        }
    }
}
