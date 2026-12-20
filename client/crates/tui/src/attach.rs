//! Long pastes and images, which the composer shows as short placeholders.

use std::collections::BTreeMap;
use std::ops::Range;

use acp_client::schema as acp;
use serde::{Deserialize, Serialize};
use sub_core::Message;

const PASTE: &str = "[Pasted text #";
const IMAGE: &str = "[Image #";
/// Pastes longer than this are shown as a placeholder.
const LONG_CHARS: usize = 800;
const LONG_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paste {
    pub number: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// Base64.
    pub data: String,
    pub mime: &'static str,
}

/// Everything attached since the start; messages taken back or sent again
/// need only their text.
#[derive(Debug, Default)]
pub struct Attachments {
    pastes: BTreeMap<u32, String>,
    images: BTreeMap<u32, Image>,
    last: u32,
}

impl Attachments {
    /// What to show for pasted text: itself, or a placeholder.
    pub fn paste(&mut self, text: String) -> String {
        if text.chars().count() <= LONG_CHARS && text.lines().count() <= LONG_LINES {
            return text;
        }
        self.last += 1;
        let label = label(self.last, &text);
        self.pastes.insert(self.last, text);
        label
    }

    pub fn image(&mut self, image: Image) -> String {
        self.last += 1;
        self.images.insert(self.last, image);
        format!("{IMAGE}{}]", self.last)
    }

    /// The message for a text with placeholders.
    pub fn message(&self, text: String) -> Message {
        let mut content = vec![self.expand(&text).into()];
        for range in chips(&text) {
            if let Some(Image { data, mime }) =
                number(&text[range], IMAGE).and_then(|number| self.images.get(&number))
            {
                content.push(acp::ContentBlock::Image(acp::ImageContent::new(
                    data, *mime,
                )));
            }
        }
        Message { text, content }
    }

    /// The text with all pastes in it.
    pub fn expand(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for range in chips(text) {
            if let Some(paste) = self.pasted(&text[range.clone()]) {
                out.push_str(&text[done..range.start]);
                out.push_str(paste);
                done = range.end;
            }
        }
        out.push_str(&text[done..]);
        out
    }

    fn pasted(&self, chip: &str) -> Option<&str> {
        let number = number(chip, PASTE)?;
        self.pastes.get(&number).map(String::as_str)
    }

    /// The pastes a text refers to.
    pub fn pastes(&self, text: &str) -> Vec<Paste> {
        chips(text)
            .into_iter()
            .filter_map(|range| {
                let chip = &text[range];
                Some(Paste {
                    number: number(chip, PASTE)?,
                    text: self.pasted(chip)?.to_string(),
                })
            })
            .collect()
    }

    /// Makes the pastes of an old message known again and returns its text,
    /// with new numbers where others have taken the old ones.
    pub fn restore(&mut self, text: &str, pastes: &[Paste]) -> String {
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for range in chips(text) {
            let Some(old) = number(&text[range.clone()], PASTE) else {
                continue;
            };
            let Some(paste) = pastes.iter().find(|paste| paste.number == old) else {
                continue;
            };
            if self.pastes.get(&old) == Some(&paste.text) {
                continue;
            }
            self.last += 1;
            self.pastes.insert(self.last, paste.text.clone());
            out.push_str(&text[done..range.start]);
            out.push_str(&label(self.last, &paste.text));
            done = range.end;
        }
        out.push_str(&text[done..]);
        out
    }

    /// Puts placeholders back where an expanded text still has the pastes.
    pub fn fold(&self, text: &str, pastes: &[Paste]) -> String {
        let mut text = text.to_string();
        for paste in pastes {
            text = text.replacen(&paste.text, &label(paste.number, &paste.text), 1);
        }
        text
    }
}

fn label(number: u32, text: &str) -> String {
    match text.lines().count().saturating_sub(1) {
        0 => format!("{PASTE}{number}]"),
        lines => format!("{PASTE}{number} +{lines} lines]"),
    }
}

/// The text without the placeholders of images.
pub fn without_images(text: &str) -> String {
    let mut out = text.to_string();
    for range in chips(text).into_iter().rev() {
        if number(&text[range.clone()], IMAGE).is_some() {
            out.replace_range(range, "");
        }
    }
    out
}

fn number(chip: &str, kind: &str) -> Option<u32> {
    let rest = chip.strip_prefix(kind)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    rest[..digits].parse().ok()
}

/// Where a text has placeholders.
pub fn chips(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('[').map(|open| at + open) {
        at = open + 1;
        if let Some(length) = chip(&text[open..]) {
            at = open + length;
            found.push(open..at);
        }
    }
    found
}

/// The length of the placeholder a text starts with.
fn chip(text: &str) -> Option<usize> {
    let digits = |text: &str| {
        let count = text.bytes().take_while(u8::is_ascii_digit).count();
        (count > 0).then_some(count)
    };
    let paste = text.starts_with(PASTE);
    let mut at = if paste {
        PASTE.len()
    } else {
        text.strip_prefix(IMAGE)?;
        IMAGE.len()
    };
    at += digits(&text[at..])?;
    if paste && text[at..].starts_with(" +") {
        at += 2;
        at += digits(&text[at..])?;
        text[at..].strip_prefix(" lines")?;
        at += " lines".len();
    }
    text[at..].starts_with(']').then_some(at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "1\n2\n3\n4";

    #[test]
    fn long_pastes_become_placeholders_and_come_back() {
        let mut a = Attachments::default();
        assert_eq!(a.paste("a\nb\nc".into()), "a\nb\nc");
        let chip = a.paste(LONG.into());
        assert_eq!(chip, "[Pasted text #1 +3 lines]");
        assert_eq!(a.paste("x".repeat(801)), "[Pasted text #2]");
        let text = format!("look: {chip} and [Pasted text #9]");
        assert_eq!(
            a.message(text.clone()).content,
            [format!("look: {LONG} and [Pasted text #9]").into()]
        );
        assert_eq!(a.fold(&a.expand(&text), &a.pastes(&text)), text);
    }

    #[test]
    fn old_pastes_get_free_numbers() {
        let mut old = Attachments::default();
        let chip = old.paste(LONG.into());
        let pastes = old.pastes(&chip);
        let mut new = Attachments::default();
        new.paste("other\n".repeat(9));
        let text = new.restore(&chip, &pastes);
        assert_eq!(text, "[Pasted text #2 +3 lines]");
        assert_eq!(new.expand(&text), LONG);
        assert_eq!(old.restore(&chip, &pastes), chip);
    }

    #[test]
    fn images_follow_the_text_and_are_not_kept() {
        let mut a = Attachments::default();
        let image = Image {
            data: "AA==".into(),
            mime: "image/png",
        };
        let text = format!("see {}!", a.image(image));
        assert_eq!(text, "see [Image #1]!");
        assert_eq!(a.message(text.clone()).content.len(), 2);
        assert_eq!(without_images(&text), "see !");
    }

    #[test]
    fn only_whole_placeholders_count() {
        for text in ["[Image #]", "[Image #1", "[Pasted text #1 +x lines]", "[["] {
            assert!(chips(text).is_empty(), "{text}");
        }
    }
}
