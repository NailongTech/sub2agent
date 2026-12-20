//! Streaming in arbitrary pieces, hostile input, and speed.

use std::time::{Duration, Instant};

use sub_render::{
    MarkdownStream, Row, Theme, ansi_rows, copy_text, diff_rows, markdown, markdown_rows,
    plain_rows,
};
use unicode_segmentation::UnicodeSegmentation;

/// A small fixed-seed generator (xorshift), so failures can be repeated.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

const DOCUMENT: &str = "# 标题 Title\r\nIntro with **bold 中文** and [link](http://a.b/c).\n\
Setext\n---\n\n[ref]: http://ref.example\n'a title'\n\n[ref] again 👩‍💻 e\u{301}\n\n\
```rust\r\nfn main() {\n\tlet s = \"a\n   b\";\n/* open\n\n``\n```not the end\n*/ }\n```\ntext right after\n\
1. one\n   ```sh\n   echo \x1b[31mhi\x1b[0m\n   ```\n2. two\n\n   para\n- other list\n\n\n  still in it\n\
\n    indented code\n\n    more\n\n| a | 名称 |\n|---|:-:|\n| `x|y` | 二 |\n| \x1b]0;evil\x07z |\n\n\
<div>\nhtml\n</div>\n\n> quote\nlazy\n> > deep\n\n***\n~~~~ python title=x\ndef f(): return 'x'\n~~~\n~~~~\n\
> ```\n> quoted code\n\nlast ~~old~~ &#27;[31m &lt; <br> end\n```go\nfunc f() {}\n\n";

/// Every piece of Markdown syntax that could interact with its neighbours.
const PIECES: &[&str] = &[
    "\n",
    "\n",
    "\n\n",
    "\r\n",
    "\r",
    " ",
    "    ",
    "\t",
    "- ",
    "1. ",
    "2) ",
    "> ",
    "# ",
    "---",
    "===",
    "***",
    "|",
    "|-|-|",
    "| a | b |",
    "```",
    "```rust",
    "~~~",
    "`",
    "**",
    "~~",
    "~",
    "[a]",
    "[a]: /u",
    " \"t",
    "\"",
    "'t'",
    "(/x)",
    "<div>",
    "</div>",
    "<!--",
    "-->",
    "<br>",
    "&#10;",
    "&amp;",
    "word",
    "中文",
    "，",
    "👍🏽",
    "\u{301}",
    "\x1b[31m",
    "\x1b]0;",
    "\x07",
    "\x1b\\",
    "\\",
    "fn x() {}",
    "/*",
];

fn split(source: &str, random: &mut Random, width: u16) -> Vec<ratatui::text::Line<'static>> {
    let cuts: Vec<usize> = source.char_indices().map(|(at, _)| at).collect();
    let mut stream = MarkdownStream::new();
    let mut at = 0;
    let most = 1 + random.below(40);
    while at < cuts.len() {
        let next = (at + 1 + random.below(most)).min(cuts.len());
        let end = cuts.get(next).copied().unwrap_or(source.len());
        stream.push(&source[cuts[at]..end]);
        at = next;
        if random.below(3) == 0 {
            // Drawing in between, also in another width, must not matter.
            let width = if random.below(10) == 0 { 7 } else { width };
            stream.lines(width);
        }
    }
    stream.lines(width)
}

#[test]
fn any_split_of_a_stream_gives_the_same_lines() {
    let mut random = Random(0x5eed);
    for width in [0, 1, 9, 40, 100] {
        let want = markdown(DOCUMENT, width);
        for _ in 0..60 {
            assert_eq!(split(DOCUMENT, &mut random, width), want);
        }
    }
}

#[test]
fn fence_after_leading_blank_lines_does_not_show_its_opening() {
    let mut stream = MarkdownStream::new();
    stream.push("\n\n```\nx\n");
    assert_eq!(copy_text(stream.rows(30)), "x");
}

#[test]
fn definition_after_a_code_block_keeps_its_blank_row() {
    let mut stream = MarkdownStream::new();
    for chunk in ["```\nx\n```\n", "[a]: /u\n\n", "# h\n"] {
        stream.push(chunk);
        stream.rows(30);
    }
    assert_eq!(copy_text(stream.rows(30)), "x\n\n[a]: /u\n\nh");
}

#[test]
fn any_split_of_random_markdown_gives_the_same_lines() {
    let mut random = Random(0xbadc0de);
    let rounds = std::env::var("RENDER_FUZZ_ROUNDS")
        .ok()
        .and_then(|n| n.parse().ok());
    for round in 0..rounds.unwrap_or(1500) {
        let count = 1 + random.below(40);
        let source: String = (0..count)
            .map(|_| PIECES[random.below(PIECES.len())])
            .collect();
        let want = markdown(&source, 30);
        for _ in 0..4 {
            assert_eq!(split(&source, &mut random, 30), want, "{round}: {source:?}");
        }
    }
}

/// Nothing that acts on the terminal is left, and the rows fit.
#[track_caller]
fn check(rows: &[Row], width: u16) {
    for row in rows {
        for c in row.line.spans.iter().flat_map(|s| s.content.chars()) {
            let hidden = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            assert!(!c.is_control() && !hidden, "{c:?} in {row:?}");
        }
        // A character wider than the screen has nowhere else to go.
        let fits = row.line.width() <= usize::from(width).max(1);
        let text = copy_text(std::slice::from_ref(row));
        let single = text.graphemes(true).count() <= 1;
        assert!(fits || single, "{width}: {row:?}");
    }
    copy_text(rows);
}

#[test]
fn hostile_input_is_harmless_at_any_width() {
    let mut random = Random(0xfeed);
    let mut sources = vec![
        DOCUMENT.to_string(),
        "&#27;[31m `&#27;` [x&#8238;](y&#10;&#27;z) &#155;31m\n\n```a&#27;\nx".into(),
        "\u{9b}31m\u{9d}x\u{9c}\u{85}\u{7f}\0".into(),
        "> ".repeat(60) + "深 deep",
        "- ".repeat(60) + "deep",
        "|".repeat(50) + "\n" + &"|-".repeat(49) + "|\n" + &"|x".repeat(60),
        " ".repeat(300),
        "क्षि க்ஷ 한국어 ﷽ 🏳️‍🌈 👨‍👩‍👧‍👦 العربية".repeat(4),
    ];
    for _ in 0..60 {
        let count = random.below(60);
        sources.push(
            (0..count)
                .map(|_| PIECES[random.below(PIECES.len())])
                .collect(),
        );
    }
    for source in &sources {
        for width in [0, 1, 2, 3, 4, 5, 8, 13, 80, u16::MAX] {
            let changed = diff_rows("a.rs", Some("a\nb\n"), source, width, &Theme::dark());
            check(&changed, width);
            for theme in [Theme::dark(), Theme::no_color()] {
                check(&markdown_rows(source, width, &theme), width);
                check(&plain_rows(source, width, &theme), width);
                check(&ansi_rows(source, width, &theme), width);
            }
        }
    }
}

/// Input made to take quadratic time must still end quickly.
#[test]
fn pathological_input_takes_bounded_time() {
    let n = 5_000;
    let table = format!(
        "{}|\n{}|\n{}",
        "|a".repeat(1000),
        "|-".repeat(1000),
        "|x\n".repeat(5000)
    );
    let sources = [
        "> ".repeat(n),
        "- ".repeat(n),
        "* a\n".repeat(n),
        "[".repeat(n),
        "![".repeat(n),
        "**a ".repeat(n),
        "`".repeat(n) + " " + &"`a".repeat(n),
        "[a]: /u\n".repeat(n),
        "```\n".repeat(n),
        "```rust\n".to_string() + &"/*".repeat(n),
        "<!--\n".repeat(n),
        "a\u{301}".repeat(n),
        "\u{301}".repeat(n),
        "\u{1b}[".repeat(n),
        " ".repeat(n),
        "x".repeat(n * 10),
        table,
    ];
    for source in &sources {
        for (name, run) in [
            ("markdown", (|s| drop(markdown(s, 80))) as fn(&str)),
            ("plain", |s| drop(plain_rows(s, 80, &Theme::dark()))),
            ("ansi", |s| drop(ansi_rows(s, 80, &Theme::dark()))),
            ("diff", |s| {
                let old: String = s.chars().rev().collect();
                drop(diff_rows("a.rs", Some(&old), s, 80, &Theme::dark()));
            }),
        ] {
            let start = Instant::now();
            run(source);
            let time = start.elapsed();
            let head: String = source.chars().take(12).collect();
            assert!(time < Duration::from_secs(10), "{name} {head:?}: {time:?}");
        }
    }
}

/// Timings: `cargo test --release -p sub-render -- --ignored --nocapture`.
#[test]
#[ignore = "timing, only meaningful in release mode"]
fn speed() {
    fn time<T>(name: &str, limit: u64, run: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = run();
        let took = start.elapsed();
        println!("{name}: {took:?}");
        assert!(took < Duration::from_millis(limit), "{name} took {took:?}");
        result
    }
    time("first input without code", 5, || {
        markdown("hello **world**", 80)
    });
    time("load grammars", 50, sub_render::preload_highlighting);
    time("first rust block", 100, || {
        markdown("```rust\nfn main() {}\n```", 80)
    });
    time("second rust block", 10, || {
        markdown("```rust\nfn main() {}\n```", 80)
    });

    let part = DOCUMENT.trim_end().to_string() + "\n```\n\n";
    let document = part.repeat((1 << 20) / part.len() + 1);
    time("1 MB document", 8000, || markdown(&document, 100));
    let prose = "Some *prose* with 中文 and `code` in it, again and again.\n\n".repeat(18_000);
    time("1 MB prose", 1500, || markdown(&prose, 100));
    time("1 MB ansi", 1500, || ansi_rows(&prose, 100, &Theme::dark()));
    time("1 MB plain", 1500, || {
        plain_rows(&prose, 100, &Theme::dark())
    });
    time("1 MB diff", 3000, || {
        diff_rows("a.md", None, &prose, 100, &Theme::dark())
    });

    // A draw after each small piece, as while an answer comes in.
    let code = format!(
        "```rust\n{}",
        "    let value = compute(a, \"b\"); // why\n".repeat(5000)
    );
    let list = "- an item with some words\n".repeat(500);
    for (name, text) in [
        ("prose", &prose),
        ("one long code block", &code),
        ("one long list", &list),
    ] {
        let mut stream = MarkdownStream::new();
        let mut worst = Duration::ZERO;
        let mut count = 0;
        let start = Instant::now();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let mut end = rest.len().min(20);
            while !rest.is_char_boundary(end) {
                end += 1;
            }
            stream.push(&rest[..end]);
            rest = &rest[end..];
            let draw = Instant::now();
            stream.rows(100);
            worst = worst.max(draw.elapsed());
            count += 1;
        }
        println!(
            "stream {name}: {count} draws in {:?}, worst {worst:?}",
            start.elapsed()
        );
        assert!(worst < Duration::from_millis(16), "{name}: {worst:?}");
    }
}
